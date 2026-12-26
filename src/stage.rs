//! Scoped, self-cleaning staging in the system temporary directory and detached swap handoff.
//!
//! Nothing is ever created inside `/Applications` or the target bundle's parent directory.
use crate::{Asset, Result, plist, run, signature};
use ed25519_dalek::VerifyingKey;
use std::{
    ffi::CString,
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const W_OK: std::ffi::c_int = 2;
const X_OK: std::ffi::c_int = 1;

unsafe extern "C" {
    fn access(path: *const std::ffi::c_char, amode: std::ffi::c_int) -> std::ffi::c_int;
    fn geteuid() -> u32;
}

/// An owned private (`0700`) directory inside the OS temporary directory.
/// Automatically removed on drop unless ownership is transferred via [`TempDir::into_path`].
pub(crate) struct TempDir {
    path: Option<PathBuf>,
}

impl TempDir {
    pub(crate) fn new(prefix: &str) -> Result<Self> {
        let template = std::env::temp_dir().join(format!("{prefix}.XXXXXXXX"));
        let created = run("/usr/bin/mktemp", &["-d", path_str(&template)?])?;
        Ok(Self {
            path: Some(PathBuf::from(created)),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.path.as_deref().expect("TempDir already consumed")
    }

    fn into_path(mut self) -> PathBuf {
        self.path.take().expect("TempDir already consumed")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            remove_dir_all_force(&path);
        }
    }
}

fn remove_dir_all_force(path: &Path) {
    if fs::remove_dir_all(path).is_ok() {
        return;
    }
    make_tree_writable(path);
    let _ = fs::remove_dir_all(path);
}

fn make_tree_writable(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        let mode = meta.permissions().mode();
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700));
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_tree_writable(&entry.path());
            }
        }
    }
}

/// Scoped disk image mount that always detaches (falling back to `-force` if busy).
struct MountedImage {
    mount_point: Option<PathBuf>,
}

impl MountedImage {
    fn attach(dmg: &Path, mount_point: &Path) -> Result<Self> {
        run(
            "/usr/bin/hdiutil",
            &[
                "attach",
                "-readonly",
                "-nobrowse",
                "-noautoopen",
                "-mountpoint",
                path_str(mount_point)?,
                path_str(dmg)?,
            ],
        )?;
        Ok(Self {
            mount_point: Some(mount_point.to_path_buf()),
        })
    }

    fn detach(mut self) -> Result<()> {
        let Some(mount_point) = self.mount_point.take() else {
            return Ok(());
        };
        Self::detach_path(&mount_point)
    }

    fn detach_path(mount_point: &Path) -> Result<()> {
        let mount = path_str(mount_point)?;
        if run("/usr/bin/hdiutil", &["detach", mount]).is_ok() {
            return Ok(());
        }
        run("/usr/bin/hdiutil", &["detach", "-force", mount])?;
        Ok(())
    }
}

impl Drop for MountedImage {
    fn drop(&mut self) {
        if let Some(mount_point) = self.mount_point.take() {
            let _ = Self::detach_path(&mount_point);
        }
    }
}

struct VerifiedDmg {
    _dir: TempDir,
    path: PathBuf,
}

impl VerifiedDmg {
    fn path(&self) -> &Path {
        &self.path
    }
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| "Invalid path".into())
}

fn has_access(path: &Path, mode: std::ffi::c_int) -> Result<bool> {
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "Invalid path")?;
    Ok(unsafe { access(c_path.as_ptr(), mode) } == 0)
}

/// Stateless preflight check: verify both the bundle and its enclosing directory can be swapped
/// without writing a single file to `/Applications` or the target directory.
pub(crate) fn ensure_writable(app: &Path) -> Result<()> {
    let _ = path_str(app)?;
    let app_meta = fs::metadata(app)?;
    if !app_meta.is_dir() {
        return Err("Expected an application bundle directory".into());
    }
    let parent = app.parent().ok_or("Missing parent")?;
    let _ = path_str(parent)?;
    if !has_access(parent, W_OK | X_OK)? {
        return Err("Enclosing folder is not writable".into());
    }
    if !has_access(app, W_OK | X_OK)? {
        return Err("Application bundle is not writable".into());
    }
    let parent_meta = fs::metadata(parent)?;
    if parent_meta.mode() & 0o1000 != 0 {
        let euid = unsafe { geteuid() };
        if euid != 0 && app_meta.uid() != euid && parent_meta.uid() != euid {
            return Err("Application bundle cannot be replaced in sticky folder".into());
        }
    }
    Ok(())
}

pub(crate) fn select_single_app(
    entries: impl IntoIterator<Item = (PathBuf, bool)>,
) -> Result<PathBuf> {
    let mut bundles = entries
        .into_iter()
        .filter(|(path, _)| path.extension().is_some_and(|x| x == "app"));
    let (source, is_dir) = bundles.next().ok_or("Missing app")?;
    if !is_dir || bundles.next().is_some() {
        return Err("Expected one app bundle".into());
    }
    Ok(source)
}

pub(crate) fn validate_bundle_identity(
    expected_id: &str,
    expected_version: &str,
    actual_id: &str,
    actual_version: &str,
) -> Result<()> {
    if actual_id != expected_id || actual_version != expected_version {
        return Err("Unexpected bundle identity or version".into());
    }
    Ok(())
}

fn acquire_verified_dmg(
    key: &VerifyingKey,
    image: &Asset,
    sig: &[u8],
    downloaded: Option<&Path>,
) -> Result<VerifiedDmg> {
    if let Some(source) = downloaded {
        // Verify before allocating any temporary disk space; writing the verified bytes into
        // our private 0700 temp dir eliminates TOCTOU before mounting.
        let bytes = signature::read_bounded(source)?;
        signature::verify_bytes(key, &bytes, &image.digest, sig)?;
        let dir = TempDir::new("mac-app-updater-dmg")?;
        let path = dir.path().join("release.dmg");
        fs::write(&path, bytes)?;
        return Ok(VerifiedDmg { _dir: dir, path });
    }
    let dir = TempDir::new("mac-app-updater-dmg")?;
    let path = dir.path().join("release.dmg");
    let max_size = signature::MAX_IMAGE_BYTES.to_string();
    run(
        "/usr/bin/curl",
        &[
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--max-time",
            "600",
            "--max-filesize",
            &max_size,
            "-o",
            path_str(&path)?,
            &image.url,
        ],
    )?;
    let bytes = signature::read_bounded(&path)?;
    signature::verify_bytes(key, &bytes, &image.digest, sig)?;
    Ok(VerifiedDmg { _dir: dir, path })
}

fn extract_app(dmg: &Path, destination: &Path) -> Result<()> {
    let mount_dir = TempDir::new("mac-app-updater-mount")?;
    let mount_point = mount_dir.path().join("image");
    let mounted = MountedImage::attach(dmg, &mount_point)?;
    let entries = fs::read_dir(&mount_point)?
        .map(|entry| {
            let entry = entry?;
            Ok((entry.path(), entry.file_type()?.is_dir()))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    let source = select_single_app(entries)?;
    let copy_result = run(
        "/usr/bin/ditto",
        &[path_str(&source)?, path_str(destination)?],
    );
    let detach_result = mounted.detach();
    copy_result?;
    detach_result
}

fn verify_staged_app(staged: &Path, expected_id: &str, approved: &str) -> Result<()> {
    validate_bundle_identity(
        expected_id,
        approved,
        &plist(staged, "CFBundleIdentifier")?,
        &plist(staged, "CFBundleShortVersionString")?,
    )?;
    // A signed release may carry a new key for the next update.
    signature::public_key(staged)?;
    run(
        "/usr/bin/codesign",
        &["--verify", "--strict", "--deep", path_str(staged)?],
    )?;
    Ok(())
}

fn spawn_swap(pid: u32, handoff: TempDir, target: &Path) -> Result<()> {
    let dir = path_str(handoff.path())?.to_owned();
    Command::new("/bin/sh")
        .args([
            "-c",
            include_str!("swap.sh"),
            "swap",
            &pid.to_string(),
            &dir,
            path_str(target)?,
        ])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Ownership of the temporary handoff directory now belongs to swap.sh.
    let _ = handoff.into_path();
    Ok(())
}

pub(crate) fn install(
    app: &Path,
    image: &Asset,
    approved: &str,
    pid: u32,
    downloaded: Option<&Path>,
) -> Result<()> {
    ensure_writable(app)?;
    let key = signature::public_key(app)?;
    let expected_id = plist(app, "CFBundleIdentifier")?;
    let sig = image.fetch_signature()?;

    let verified_dmg = acquire_verified_dmg(&key, image, &sig, downloaded)?;
    let handoff = TempDir::new("mac-app-updater")?;
    let staged = handoff.path().join("new.app");
    extract_app(verified_dmg.path(), &staged)?;
    drop(verified_dmg);

    verify_staged_app(&staged, &expected_id, approved)?;
    spawn_swap(pid, handoff, app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_dir_cleans_up_even_with_readonly_subdirectories() {
        let created;
        {
            let dir = TempDir::new("updater-temp-test").unwrap();
            created = dir.path().to_path_buf();
            let sub = created.join("nested");
            fs::create_dir(&sub).unwrap();
            fs::write(sub.join("file"), b"data").unwrap();
            fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap();
        }
        assert!(!created.exists());
    }

    #[test]
    fn ensure_writable_is_stateless_and_checks_bundle_and_parent() {
        let root = TempDir::new("updater-writable-test").unwrap();
        let app = root.path().join("Demo.app");
        fs::create_dir(&app).unwrap();

        ensure_writable(&app).unwrap();
        // Verify nothing was created inside the enclosing folder.
        let entries: Vec<_> = fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec!["Demo.app"]);

        // Read-only bundle must fail.
        fs::set_permissions(&app, fs::Permissions::from_mode(0o555)).unwrap();
        assert!(ensure_writable(&app).is_err());
        fs::set_permissions(&app, fs::Permissions::from_mode(0o755)).unwrap();

        // Read-only parent must fail.
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o555)).unwrap();
        assert!(ensure_writable(&app).is_err());
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn select_single_app_enforces_exact_directory_bundle() {
        assert!(select_single_app([]).is_err());
        assert!(select_single_app([(PathBuf::from("/mnt/App.app"), false)]).is_err());
        assert!(
            select_single_app([
                (PathBuf::from("/mnt/A.app"), true),
                (PathBuf::from("/mnt/B.app"), true),
            ])
            .is_err()
        );
        assert_eq!(
            select_single_app([
                (PathBuf::from("/mnt/Applications"), false),
                (PathBuf::from("/mnt/App.app"), true),
            ])
            .unwrap(),
            PathBuf::from("/mnt/App.app")
        );
    }

    #[test]
    fn validate_bundle_identity_checks_both_fields() {
        validate_bundle_identity("com.example.app", "1.2.3", "com.example.app", "1.2.3").unwrap();
        assert!(
            validate_bundle_identity("com.example.app", "1.2.3", "com.other.app", "1.2.3").is_err()
        );
        assert!(
            validate_bundle_identity("com.example.app", "1.2.3", "com.example.app", "1.2.4")
                .is_err()
        );
    }

    fn run_swap(pid: u32, dir: &Path, target: &Path, opener: &str, max_wait: u32) -> bool {
        Command::new("/bin/sh")
            .args([
                "-c",
                include_str!("swap.sh"),
                "swap",
                &pid.to_string(),
                dir.to_str().unwrap(),
                target.to_str().unwrap(),
                opener,
                &max_wait.to_string(),
            ])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn extract_app_mounts_extracts_and_detaches_cleanly_on_success_and_error() {
        // `hdiutil` requires host DiskImages Mach IPC, which is unavailable inside the Nix sandbox.
        if std::env::var_os("NIX_BUILD_TOP").is_some() {
            return;
        }
        let src = TempDir::new("updater-dmg-src").unwrap();
        let app = src.path().join("Demo.app/Contents");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("marker"), b"hello").unwrap();

        let dmg_dir = TempDir::new("updater-dmg-out").unwrap();
        let dmg = dmg_dir.path().join("demo.dmg");
        run(
            "/usr/bin/hdiutil",
            &[
                "create",
                "-srcfolder",
                src.path().to_str().unwrap(),
                "-format",
                "UDRO",
                dmg.to_str().unwrap(),
            ],
        )
        .unwrap();

        let out = TempDir::new("updater-extract-out").unwrap();
        let dest = out.path().join("new.app");
        extract_app(&dmg, &dest).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("Contents/marker")).unwrap(),
            "hello"
        );

        // Error path: a DMG with no .app bundle must still detach cleanly.
        let empty_src = TempDir::new("updater-dmg-empty").unwrap();
        fs::write(empty_src.path().join("README.txt"), b"no app").unwrap();
        let empty_dmg = dmg_dir.path().join("empty.dmg");
        run(
            "/usr/bin/hdiutil",
            &[
                "create",
                "-srcfolder",
                empty_src.path().to_str().unwrap(),
                "-format",
                "UDRO",
                empty_dmg.to_str().unwrap(),
            ],
        )
        .unwrap();
        let dest2 = out.path().join("missing.app");
        assert!(extract_app(&empty_dmg, &dest2).is_err());
        assert!(!dest2.exists());
    }

    #[test]
    fn swap_replaces_bundle_leaves_parent_clean_and_deletes_readonly_backup() {
        let apps = TempDir::new("updater-apps").unwrap();
        let target = apps.path().join("Demo.app");
        let ro_sub = target.join("Contents/Resources");
        fs::create_dir_all(&ro_sub).unwrap();
        fs::write(ro_sub.join("version"), b"1.0.0").unwrap();
        fs::set_permissions(&ro_sub, fs::Permissions::from_mode(0o555)).unwrap();

        let handoff = TempDir::new("updater-handoff").unwrap();
        let staged = handoff.path().join("new.app");
        fs::create_dir_all(staged.join("Contents/Resources")).unwrap();
        fs::write(staged.join("Contents/Resources/version"), b"2.0.0").unwrap();

        let handoff_path = handoff.into_path();
        // Use a PID that has already exited.
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let dead_pid = child.id();
        let _ = child.wait();

        assert!(run_swap(
            dead_pid,
            &handoff_path,
            &target,
            "/usr/bin/true",
            10
        ));
        assert_eq!(
            fs::read_to_string(target.join("Contents/Resources/version")).unwrap(),
            "2.0.0"
        );
        assert!(!handoff_path.exists());
        let parent_entries: Vec<_> = fs::read_dir(apps.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(parent_entries, vec!["Demo.app"]);
    }

    #[test]
    fn swap_rolls_back_and_cleans_up_when_reopen_fails() {
        let apps = TempDir::new("updater-apps-rollback").unwrap();
        let target = apps.path().join("Demo.app");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("marker"), b"old").unwrap();

        let handoff = TempDir::new("updater-handoff-rollback").unwrap();
        let staged = handoff.path().join("new.app");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("marker"), b"broken").unwrap();

        let handoff_path = handoff.into_path();
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let dead_pid = child.id();
        let _ = child.wait();

        assert!(!run_swap(
            dead_pid,
            &handoff_path,
            &target,
            "/usr/bin/false",
            10
        ));
        assert_eq!(fs::read_to_string(target.join("marker")).unwrap(), "old");
        assert!(!handoff_path.exists());
        let parent_entries: Vec<_> = fs::read_dir(apps.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(parent_entries, vec!["Demo.app"]);
    }

    #[test]
    fn swap_cleans_up_on_timeout_and_missing_target() {
        // Timeout while current process is still alive.
        let apps = TempDir::new("updater-apps-timeout").unwrap();
        let target = apps.path().join("Demo.app");
        fs::create_dir_all(&target).unwrap();
        let handoff = TempDir::new("updater-handoff-timeout").unwrap();
        fs::create_dir_all(handoff.path().join("new.app")).unwrap();
        let handoff_path = handoff.into_path();
        assert!(!run_swap(
            std::process::id(),
            &handoff_path,
            &target,
            "/usr/bin/true",
            1
        ));
        assert!(!handoff_path.exists());
        assert!(target.exists());

        // Missing target failure must also clean up handoff directory.
        let handoff2 = TempDir::new("updater-handoff-missing").unwrap();
        fs::create_dir_all(handoff2.path().join("new.app")).unwrap();
        let handoff2_path = handoff2.into_path();
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let dead_pid = child.id();
        let _ = child.wait();
        assert!(!run_swap(
            dead_pid,
            &handoff2_path,
            &apps.path().join("Missing.app"),
            "/usr/bin/true",
            5
        ));
        assert!(!handoff2_path.exists());
    }
}
