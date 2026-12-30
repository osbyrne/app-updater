#!/bin/zsh
set -euo pipefail
destination=${1:A}
cd "${0:A:h}"
blood_bin="${BLOOD_BIN:-$(command -v blood || true)}"
if [[ -z "$blood_bin" ]]; then
  echo "Missing blood compiler on PATH (or set BLOOD_BIN)" >&2
  exit 1
fi
export BLOOD_CC="${BLOOD_CC:-/usr/bin/clang}"
export SDKROOT="${SDKROOT:-$(/usr/bin/xcrun --sdk macosx --show-sdk-path)}"
mkdir -p "${destination:h}"
"$blood_bin" build app_updater_macos --release --emit cdylib -o "$destination"
# Artifact construction owns the install name; consumers must not patch it.
if [[ "$(uname -s)" == "Darwin" ]]; then
  install_name_tool -id "@rpath/libapp_updater.dylib" "$destination"
fi
