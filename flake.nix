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
      mac-app-updater = pkgs.callPackage ./default.nix { inherit blood; };
    in
    {
      packages.${system} = {
        inherit blood mac-app-updater;
        default = mac-app-updater;
      };

      checks.${system}.default = mac-app-updater;

      devShells.${system}.default = pkgs.mkShell {
        packages = [ blood ];
      };
    };
}
