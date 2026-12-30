{
  lib,
  stdenv,
  blood,
  cctools,
}:
let
  version = "1.1.0";
  artifactPaths = {
    helper = "bin/app-updater";
    library = "lib/libapp_updater.dylib";
    manifest = "share/app-updater/manifest.json";
  };
  installName = "@rpath/libapp_updater.dylib";
in
stdenv.mkDerivation {
  pname = "app-updater";
  inherit version;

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

  # cctools supplies install_name_tool on Darwin. The library is stamped with
  # its final reusable identity here, so consumers never patch it themselves.
  nativeBuildInputs = lib.optional stdenv.hostPlatform.isDarwin cctools;

  buildPhase = ''
    runHook preBuild
    export HOME="$TMPDIR" BLOOD_CC="$(command -v clang)" BLOOD_OFFLINE=1
    ${blood}/libexec/blood/blood build app_updater_macos --release --emit cdylib -o libapp_updater.dylib
    ${blood}/libexec/blood/blood build app_updater_macos.main --release --emit exe -o app-updater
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
    cp libapp_updater.dylib "$out/lib/libapp_updater.dylib"
    cp app-updater "$out/bin/app-updater"
    chmod 755 "$out/lib/libapp_updater.dylib" "$out/bin/app-updater"
    runHook postInstall
  '';

  postInstall = lib.optionalString stdenv.hostPlatform.isDarwin ''
    ${cctools}/bin/install_name_tool -id ${installName} "$out/lib/libapp_updater.dylib"
  '';

  passthru = {
    inherit artifactPaths installName version;
    targetSystem = "aarch64-darwin";
  };

  meta = {
    description = "GitHub release and Nix App Store updates for Apple Silicon macOS apps";
    mainProgram = "app-updater";
    platforms = [ "aarch64-darwin" ];
  };
}
