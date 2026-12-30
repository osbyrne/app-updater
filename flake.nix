{
  description = "GitHub release and Nix App Store updates for Apple Silicon macOS apps";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      system = "aarch64-darwin";
      pkgs = nixpkgs.legacyPackages.${system};
      blood = pkgs.stdenv.mkDerivation {
        pname = "blood";
        version = "0.0.22";
        src = pkgs.fetchurl {
          url = "https://github.com/anomalyco/blood/releases/download/v0.0.22/blood-0.0.22-macos-arm64.tar.gz";
          sha256 = "c25990eff1787df0a1be04a66173f5f46c32d0c9c90766ec3b28a70d6f17d5c4";
        };
        sourceRoot = ".";
        dontFixup = true;
        installPhase = ''
          mkdir -p "$out/libexec/blood" "$out/bin"
          cp -R blood blood-dev share std-store "$out/libexec/blood/"
          chmod +x "$out/libexec/blood/blood" "$out/libexec/blood/blood-dev"
          cat > "$out/bin/blood" <<EOF
          #!/bin/sh
          set -eu
          if [ -z "\''${IN_NIX_BUILD:-}" ] && [ -z "\''${BLOOD_USE_NIX_CC:-}" ]; then
            unset DEVELOPER_DIR SDKROOT CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH OBJC_INCLUDE_PATH LIBRARY_PATH NIX_CFLAGS_COMPILE NIX_LDFLAGS MACOSX_DEPLOYMENT_TARGET CC CXX
            export PATH="/usr/bin:/bin:/usr/sbin:/sbin:\$PATH"
            export BLOOD_CC="/usr/bin/clang"
            if [ -x /usr/bin/xcrun ]; then
              export SDKROOT="\$(/usr/bin/xcrun --sdk macosx --show-sdk-path)"
            fi
          fi
          exec "$out/libexec/blood/blood" "\$@"
          EOF
          chmod +x "$out/bin/blood"
          ln -s "$out/libexec/blood/blood-dev" "$out/bin/blood-dev"
        '';
      };

      app-updater-helper = pkgs.callPackage ./default.nix { inherit blood; };
      app-updater-dylib = pkgs.runCommand "app-updater-dylib-${app-updater-helper.version}"
        {
          inherit (app-updater-helper) version;
          passthru = {
            artifactPath = app-updater-helper.artifactPaths.library;
            inherit (app-updater-helper) targetSystem installName;
          };
          meta = {
            description = "macOS libapp_updater.dylib with a stable @rpath install name";
            platforms = [ "aarch64-darwin" ];
          };
        }
        ''
          mkdir -p "$out/lib"
          cp ${app-updater-helper}/lib/libapp_updater.dylib "$out/lib/libapp_updater.dylib"
          chmod 755 "$out/lib/libapp_updater.dylib"
        '';

      # The versioned distribution is the consumer-facing boundary: one
      # version, one target, a portable core plus the artifacts that platform
      # needs. It is intentionally not a universal single executable.
      app-updater-dist = pkgs.stdenvNoCC.mkDerivation {
        pname = "app-updater-dist";
        inherit (app-updater-helper) version;
        dontUnpack = true;
        dontConfigure = true;
        dontFixup = true;
        installPhase = ''
          runHook preInstall
          mkdir -p "$out/bin" "$out/lib" "$out/share/app-updater/blood"
          cp ${app-updater-helper}/bin/app-updater "$out/bin/app-updater"
          cp ${app-updater-dylib}/lib/libapp_updater.dylib "$out/lib/libapp_updater.dylib"
          cp -R ${./app_updater} "$out/share/app-updater/blood/app_updater"
          chmod -R u+w "$out/share/app-updater/blood/app_updater"
          chmod 755 "$out/bin/app-updater" "$out/lib/libapp_updater.dylib"
          cat > "$out/share/app-updater/manifest.json" <<EOF
          {
            "schemaVersion": 1,
            "name": "app-updater",
            "version": "${app-updater-helper.version}",
            "targetSystem": "${app-updater-helper.targetSystem}",
            "artifacts": {
              "helper": {
                "path": "${app-updater-helper.artifactPaths.helper}",
                "type": "executable"
              },
              "library": {
                "path": "${app-updater-helper.artifactPaths.library}",
                "type": "mach-o-dylib",
                "installName": "${app-updater-helper.installName}"
              },
              "portable": {
                "path": "share/app-updater/blood/app_updater",
                "type": "blood-package"
              }
            }
          }
          EOF
          runHook postInstall
        '';
        passthru = {
          inherit (app-updater-helper) version targetSystem;
          artifactPaths = app-updater-helper.artifactPaths // {
            portable = "share/app-updater/blood/app_updater";
            manifest = "share/app-updater/manifest.json";
          };
        };
        meta = {
          description = "Versioned app-updater distribution (helper, macOS dylib, manifest)";
          platforms = [ "aarch64-darwin" ];
        };
      };

      distributionCheck = pkgs.runCommand "app-updater-distribution-check"
        {
          nativeBuildInputs = [ pkgs.jq pkgs.cctools ];
          meta.platforms = [ "aarch64-darwin" ];
        }
        ''
          set -euo pipefail
          dist=${app-updater-dist}
          manifest="$dist/share/app-updater/manifest.json"

          # Manifest metadata must match the package manifests.
          jq -e '.schemaVersion == 1' "$manifest" >/dev/null
          test "$(jq -r .name "$manifest")" = "app-updater"
          test "$(jq -r .version "$manifest")" = "${app-updater-helper.version}"
          test "$(jq -r .version "$manifest")" = "$(sed -n 's/.*version = "\([^"]*\)".*/\1/p' ${./default.nix} | head -1)"
          test "$(jq -r .version "$manifest")" = "$(sed -n 's/.*version: "\([^"]*\)".*/\1/p' ${./package.blood})"
          test "$(jq -r .targetSystem "$manifest")" = "aarch64-darwin"

          # Manifest paths must be the actual artifact locations and types.
          helper="$dist/$(jq -r '.artifacts.helper.path' "$manifest")"
          library="$dist/$(jq -r '.artifacts.library.path' "$manifest")"
          test -x "$helper"
          test -f "$library"
          test "$(jq -r '.artifacts.helper.path' "$manifest")" = "${app-updater-helper.artifactPaths.helper}"
          test "$(jq -r '.artifacts.library.path' "$manifest")" = "${app-updater-helper.artifactPaths.library}"
          test "$(jq -r '.artifacts.library.installName' "$manifest")" = "@rpath/libapp_updater.dylib"
          portable="$dist/$(jq -r '.artifacts.portable.path' "$manifest")"
          test -f "$portable/package.blood"
          test "$(jq -r '.artifacts.portable.path' "$manifest")" = "share/app-updater/blood/app_updater"
          test "$(sed -n 's/.*version: "\([^"]*\)".*/\1/p' "$portable/package.blood")" = "$(jq -r .version "$manifest")"

          # The reusable dylib must carry the normalized install name.
          test "$(otool -D "$library" | tail -1)" = "@rpath/libapp_updater.dylib"
          ! otool -L "$helper" "$library" | grep -q /nix/store
          ! otool -L "$helper" "$library" | grep -E -i 'libswift|Xcode\.app|CommandLineTools'

          touch "$out"
        '';
    in
    {
      packages.${system} = {
        inherit blood app-updater-dist;
        app-updater = app-updater-helper;
        app-updater-dylib = app-updater-dylib;
        app-updater-helper = app-updater-helper;
        default = app-updater-helper;
      };

      checks.${system} = {
        default = app-updater-helper;
        distribution = distributionCheck;
      };

      # Small reusable helper for consumers that bundle updater artifacts.
      lib = {
        # Returns the package outputs a macOS app bundle needs. Consumers
        # should never invoke build-library.sh or patch install names.
        macosArtifacts = {
          helper = app-updater-helper;
          library = app-updater-dylib;
          distribution = app-updater-dist;
          manifest = "${app-updater-dist}/share/app-updater/manifest.json";
        };
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = [ blood ];
      };
    };
}
