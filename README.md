# App updater

The portable Blood workspace member `app_updater` provides channel detection, release discovery and installation handoff. Apple binary names remain stable for existing clients.

Use `Client.check()` for a release with notes and an optional installable artifact. After approval, call `Client.install(version, gui_pid, bundle_path)`. The PID belongs to the interactive app, even when a worker calls the API.

- On macOS, send the returned `MacRequest.json` to the bundled dylib. Quit only after a successful response for the approved version. Swift clients can use `AppUpdater` and Rust clients can use `bindings/rust` with the bundled command.
- On Windows, the backend rechecks the exact MSI against the GitHub release digest. It starts a user-session PowerShell waiter and returns `Restarting`. Quit gracefully. The waiter checks the process start time, waits up to 30 seconds, rechecks the file digest and runs Windows Installer. Only exit code zero relaunches the original executable. Build the required adjacent verifier with `windows/build.ps1 -PublicKey update-ed25519.pub -UpgradeCode <MSI-UpgradeCode> -Destination app-update-verify.exe`. It checks the detached Ed25519 signature, UpgradeCode and ProductVersion before handoff.
- Nix, Flatpak and development installs receive release information without a standalone installer. Let the owning manager activate the update. Only Nix App Store on macOS coordinates restarts of running managed applications.

For phase reporting, supply a private per-operation directory as `Client.session`, CLI `APP_UPDATER_SESSION`, Swift `UpdateSession` or Rust `update_with_session`. Read `phase` and create `cancel` to request cancellation at the next checkpoint. Downloads may finish first. Once handed off, installation is final. Remove the directory after the call returns. JSON failures include a stable `code` and human-readable `error`.

Run `cargo test --manifest-path bindings/rust/Cargo.toml` for the Rust binding. Run the Blood and Swift checks below from the workspace root.

## Apple Silicon macOS backend

A Blood library, bundled command, and C/Swift dynamic library for Apple Silicon macOS (`aarch64-darwin`), extracted from [MacClean](https://github.com/osbyrne/macclean). Use an exact DMG filename pattern for Apple Silicon. The GitHub repository must publish stable semantic versions with GitHub SHA-256 asset digests, one code-signed app per disk image, and a detached Ed25519 signature alongside each image. Ad hoc macOS code signatures are supported.

SHA-256 verification uses Apple `CommonCrypto` (`CC_SHA256`) and strict Ed25519 verification uses vendored Cure53-audited [Monocypher 4.0.2](https://monocypher.org/) (`monocypher-ed25519`), so the resulting binary and dylib link only `/usr/lib/libSystem.B.dylib`.

Build the standalone helper with `blood build mac_app_updater.main --release --emit exe -o mac-app-updater`. Copy the binary into your app’s `Contents/MacOS` and sign it before signing the outer bundle. Blood apps can import `mac_app_updater` directly as a package dependency (`blood pkg add github:osbyrne/app-updater@<rev>`).

```sh
helper="Example.app/Contents/MacOS/mac-app-updater"
"$helper" owner/example 'Example-{version}-arm64.dmg' "$HOME/.config/nix-app-store"
```

The check returns JSON. For channel `github`, present `available` if non-null. After explicit approval, repeat the command with the approved version and running app PID appended as two arguments. Exit the host only on success. The updater checks writability before downloading, rechecks the release, verifies SHA-256 and Ed25519 before mounting the image, stages on the same volume under `~/Library/Application Support/AppUpdater`, verifies the bundle identifier, version, next public key and macOS code integrity, then waits up to 30 seconds for exit before swapping and reopening. Both the app bundle and its enclosing folder must be writable. A failed launch check swaps the original back. An interrupted swap can leave the original in the transaction directory until recovery.

For channel `nix`, never replace the bundle. A unique matching GitHub root input in the given flake lock is returned as `input`. Store clients can call `open_store_updates()` or run the helper with the single argument `store` to open Updates. Offer this when `managed` is true (a matching input and an active user or system applications link). Other Nix users should update their owning profile or flake. The store itself can apply the input directly.

Run `blood check`, `blood lint`, `blood test`, and `swift test`.

## Release signing

Generate a distinct Ed25519 key pair per app. Store the base64-encoded 32-byte private seed in the repository’s `MAC_APP_UPDATE_KEY` Actions secret. Commit only the base64-encoded 32-byte public key as `update-ed25519.pub` and copy it to `Contents/Resources/update-ed25519.pub` before signing the app. A new installation must already contain a trusted key to use this updater.

On a macOS runner, after all packaging and any Apple notarization and stapling, use this repository’s composite action pinned to the same commit as the library. Pass the release directory as `directory` and expose the secret only to that step as `MAC_APP_UPDATE_KEY`. It runs `swift sign.swift <directory>` from the client repo root, checks that the public key matches and signs each final DMG, MSI and ZIP. Publish the raw 64-byte signatures alongside the assets as `<filename>.sig`. The signature covers the complete unmodified file. The updater accepts images up to 512 MiB.

Trust comes from the installed bundle. A missing or invalid signature stops installation before mounting. macOS still applies its own security policy when opening apps. Keep independent key backups. For rotation, sign a transition release with the old private key while embedding the new public key in the new bundle. Clients that skip this release will need to reinstall manually.

## Import as a module

Pin this repository by revision in Blood (`package.blood`) or Swift Package Manager.

Blood clients import `mac_app_updater` directly (no `dlopen` needed). Use `latest_release` for full GitHub metadata and `Updater.install_downloaded` when the host already downloads a DMG with progress and cancellation. The library independently rechecks the approved version, GitHub digest and signature.

Swift clients depend on the `MacAppUpdater` product. Run `./build-library.sh "/path/to/Example.app/Contents/Frameworks/libmac_app_updater.dylib"` from the same checkout with `blood` on `PATH` (or `BLOOD_BIN` set). Sign the library before signing the app. The Swift module calls Blood in process through the versioned `mac_app_updater_v1` C interface.

```swift
import MacAppUpdater

let updater = MacAppUpdater(repository: "owner/example", diskImage: "Example-{version}.dmg")
let status = try updater.check()
```

Run checks off the main actor. For `.restart(let version)`, ask the user before calling `try updater.check(approvedVersion: version)`, then terminate on success. For `.updateInput`, use `try MacAppUpdater.openStoreUpdates()` or apply that input directly inside Nix App Store. A nil action means the current version is up to date or the Nix installation is externally managed.

## Consumer updates

After pushing main, run `python3 scripts/sync-consumers.py --macclean ../macclean --macup ../MacUp --ballpoint ../ballpoint --store ../nix-app-store` with clean checkouts. Review the resulting pins, run app checks and commit each consumer separately.
