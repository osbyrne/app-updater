{
  lib,
  stdenv,
  blood,
}:
stdenv.mkDerivation {
  pname = "mac-app-updater";
  version = "0.1.0";

  src = lib.cleanSourceWith {
    src = ./.;
    filter =
      path: type:
      let
        rel = lib.removePrefix (toString ./. + "/") (toString path);
      in
      builtins.elem rel [ "package.blood" "package.lock" "workspace.blood" "app_updater" ]
      || (lib.hasPrefix "app_updater/" rel && lib.hasSuffix ".blood" rel)
      || rel == "sign.swift"
      || rel == "src"
      || (lib.hasPrefix "src/" rel && lib.hasSuffix ".blood" rel)
      || rel == "c"
      || lib.hasPrefix "c/" rel;
  };

  dontConfigure = true;
  dontFixup = true;
  doCheck = true;

  buildPhase = ''
    runHook preBuild
    export HOME="$TMPDIR" BLOOD_CC="$(command -v clang)" BLOOD_OFFLINE=1
    ${blood}/libexec/blood/blood build mac_app_updater --release --emit cdylib -o libmac_app_updater.dylib
    ${blood}/libexec/blood/blood build mac_app_updater.main --release --emit exe -o mac-app-updater
    runHook postBuild
  '';

  checkPhase = ''
    runHook preCheck
    export HOME="$TMPDIR" BLOOD_CC="$(command -v clang)" BLOOD_OFFLINE=1
    ${blood}/libexec/blood/blood check
    ${blood}/libexec/blood/blood lint
    ${blood}/libexec/blood/blood test
    runHook postCheck
  '';

  installPhase = ''
    runHook preInstall
    mkdir -p "$out/lib" "$out/bin"
    cp libmac_app_updater.dylib "$out/lib/libmac_app_updater.dylib"
    cp mac-app-updater "$out/bin/mac-app-updater"
    chmod 755 "$out/lib/libmac_app_updater.dylib" "$out/bin/mac-app-updater"
    runHook postInstall
  '';

  meta = {
    description = "GitHub release and Nix App Store updates for Apple Silicon macOS apps";
    mainProgram = "mac-app-updater";
    platforms = [ "aarch64-darwin" ];
  };
}
